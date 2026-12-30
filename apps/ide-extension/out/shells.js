"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.endShells = endShells;
function endShells(window, tell) {
    const shown = new Map();
    const watch = async (terminal) => {
        shown.set(terminal, undefined);
        const pid = await terminal.processId;
        if (shown.has(terminal))
            shown.set(terminal, pid);
    };
    const end = () => {
        for (const pid of shown.values()) {
            if (pid === undefined || !Number.isSafeInteger(pid) || pid <= 1)
                continue;
            try {
                tell(pid, "SIGHUP");
            }
            catch {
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
