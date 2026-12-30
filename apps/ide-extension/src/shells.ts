import type * as vscode from "vscode";

type Window = Pick<typeof vscode.window, "terminals" | "onDidOpenTerminal" | "onDidCloseTerminal">;

/**
 * Ends the shells and tasks the editor's own server runs once the window that shows them is gone,
 * since the page leaves without telling the server. A terminal of the host is no process here and
 * is left alone. Inputs: the window, and what signals a process. Output: what to dispose, which
 * ends them too.
 */
export function endShells(window: Window, tell: (pid: number, signal: "SIGHUP") => void): vscode.Disposable[] {
  const shown = new Map<vscode.Terminal, number | undefined>();
  const watch = async (terminal: vscode.Terminal): Promise<void> => {
    shown.set(terminal, undefined);
    const pid = await terminal.processId;
    if (shown.has(terminal)) shown.set(terminal, pid);
  };
  const end = (): void => {
    for (const pid of shown.values()) {
      if (pid === undefined || !Number.isSafeInteger(pid) || pid <= 1) continue;
      try {
        tell(pid, "SIGHUP");
      } catch {
        continue;
      }
    }
    shown.clear();
  };
  window.terminals.forEach((terminal) => void watch(terminal));
  process.once("exit", end);
  return [
    window.onDidOpenTerminal((terminal) => void watch(terminal)),
    window.onDidCloseTerminal((terminal) => shown.delete(terminal)),
    {
      dispose: () => {
        process.off("exit", end);
        end();
      },
    },
  ];
}
