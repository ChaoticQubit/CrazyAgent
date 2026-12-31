"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.endShells = endShells;
function endShells(window, tell) {
    const shown = new Map();
    const end = (terminal, pid) => {
        shown.delete(terminal);
        if (terminal.exitStatus?.code !== undefined || pid === undefined || !Number.isSafeInteger(pid) || pid <= 1)
            return;
        try {
            tell(pid, "SIGHUP");
        }
        catch {
            return;
        }
    };
    const endAll = () => [...shown].forEach(([terminal, pid]) => end(terminal, pid));
    const watch = async (terminal) => {
        shown.set(terminal, undefined);
        const pid = await terminal.processId;
        if (shown.has(terminal))
            shown.set(terminal, pid);
        else
            end(terminal, pid);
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
