"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.staged = staged;
const node_fs_1 = require("node:fs");
const node_path_1 = require("node:path");
const git_run_js_1 = require("./git-run.js");
const KEEP_MS = 5000;
const GONE = "ide_git_hold_gone";
function bytes(file) {
    try {
        return (0, node_fs_1.readFileSync)(file);
    }
    catch {
        return undefined;
    }
}
async function staged(desk, lead, args, stopped) {
    const top = desk.told([...lead, "rev-parse", "--show-toplevel"])?.trimEnd();
    if (!top)
        return desk.run(args);
    const own = desk.told([...lead, "rev-parse", "--git-path", "index"])?.trimEnd() ?? "";
    const begun = await desk.ask("git_begin", { folder: top });
    const { hold, index } = begun;
    let gone = false;
    const drop = async () => void await desk.ask("git_drop", { hold }).catch(() => undefined);
    if (typeof index !== "string" || !(0, node_path_1.isAbsolute)(index)) {
        await drop();
        throw new git_run_js_1.Refused("CrazyAgent did not say where to stage, so nothing was run. Try again.");
    }
    stopped.push(() => void drop());
    const keeping = setInterval(() => {
        desk.ask("git_keep", { hold }).catch((error) => {
            if (!(error instanceof Error) || error.message !== GONE)
                return;
            gone = true;
            desk.stop();
        });
    }, KEEP_MS);
    try {
        const before = copied((0, node_path_1.resolve)(folderOf(lead), own), index);
        const code = await desk.run(args, { GIT_INDEX_FILE: index });
        if (gone)
            throw new git_run_js_1.Refused("CrazyAgent stopped waiting for this command. What it staged was not kept; look at the changes and try again.");
        const after = bytes(index);
        if (after === undefined || before?.equals(after)) {
            await drop();
            return code;
        }
        await carried(desk, hold);
        return code;
    }
    finally {
        clearInterval(keeping);
        (0, node_fs_1.rmSync)((0, node_path_1.dirname)(index), { recursive: true, force: true });
    }
}
function folderOf(lead) {
    let folder = process.cwd();
    lead.forEach((word, at) => {
        if (word === "-C")
            folder = (0, node_path_1.resolve)(folder, lead[at + 1] ?? ".");
    });
    return folder;
}
function copied(own, index) {
    if (bytes(own) === undefined)
        return undefined;
    const { mtimeMs } = (0, node_fs_1.statSync)(own);
    (0, node_fs_1.copyFileSync)(own, index);
    const at = Math.floor(mtimeMs) / 1000;
    (0, node_fs_1.utimesSync)(index, at, at);
    return bytes(index);
}
async function carried(desk, hold) {
    try {
        const { job } = await desk.ask("git_end", { hold });
        await (0, git_run_js_1.waited)(desk, job);
    }
    catch (error) {
        const why = error instanceof git_run_js_1.Refused ? error.message : "CrazyAgent did not answer.";
        throw new git_run_js_1.Refused(`git ran, but what it staged could not be put into the project: ${why}`);
    }
}
