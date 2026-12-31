import type * as vscode from "vscode";

type Window = Pick<typeof vscode.window, "terminals" | "onDidOpenTerminal" | "onDidCloseTerminal">;

/**
 * Ends the shells and tasks the editor's own server runs once the window lets go of them. A page
 * that loads again calls them closed and leaves without telling the server, which would run them
 * on unseen. A terminal of the host is no process here and is left alone. Inputs: the window, and
 * what signals a process. Output: what to dispose, which ends the ones still shown.
 */
export function endShells(window: Window, tell: (pid: number, signal: "SIGHUP") => void): vscode.Disposable[] {
  const shown = new Map<vscode.Terminal, number | undefined>();
  const end = (terminal: vscode.Terminal, pid: number | undefined): void => {
    shown.delete(terminal);
    if (terminal.exitStatus?.code !== undefined || pid === undefined || !Number.isSafeInteger(pid) || pid <= 1) return;
    try {
      tell(pid, "SIGHUP");
    } catch {
      return;
    }
  };
  const endAll = (): void => [...shown].forEach(([terminal, pid]) => end(terminal, pid));
  const watch = async (terminal: vscode.Terminal): Promise<void> => {
    shown.set(terminal, undefined);
    const pid = await terminal.processId;
    if (shown.has(terminal)) shown.set(terminal, pid);
    else end(terminal, pid);
  };
  window.terminals.forEach((terminal) => void watch(terminal));
  process.once("exit", endAll);
  return [
    window.onDidOpenTerminal((terminal) => void watch(terminal)),
    window.onDidCloseTerminal((terminal) => end(terminal, shown.get(terminal))),
    {
      dispose: () => {
        process.off("exit", endAll);
        endAll();
      },
    },
  ];
}
