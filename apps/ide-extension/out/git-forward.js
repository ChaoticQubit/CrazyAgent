"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
const git_index_js_1 = require("./git-index.js");
const git_remote_js_1 = require("./git-remote.js");
const git_run_js_1 = require("./git-run.js");
const TWO = new Set(["-c", "-C", "--git-dir", "--work-tree", "--namespace", "--config-env"]);
const REMOTE = new Set(["fetch", "pull", "push"]);
const NEVER = new Set(["ls-remote", "clone", "submodule", "remote-https", "remote-ssh", "remote-ext", "daemon", "send-pack", "fetch-pack"]);
async function forwarded(args, at, stopped) {
    let verb = 0;
    while (verb < args.length && args[verb]?.startsWith("-"))
        verb += TWO.has(args[verb]) ? 2 : 1;
    const [lead, name = "", rest] = [args.slice(0, verb), args[verb], args.slice(verb + 1)];
    if (NEVER.has(name))
        throw new git_run_js_1.Refused(`The editor does not run git ${name}. Use your own terminal.`);
    if (REMOTE.has(name))
        return (0, git_remote_js_1.reached)(at, lead, args, stopped);
    if (name === "add" && rest.some((word) => word === "-N" || word === "--intent-to-add")) {
        throw new git_run_js_1.Refused("The editor cannot mark a new file without staging it. Stage the file instead.");
    }
    return (0, git_index_js_1.staged)(at, lead, args, stopped);
}
async function main() {
    const stopped = [];
    try {
        const at = (0, git_run_js_1.desk)(process.env);
        for (const signal of ["SIGTERM", "SIGINT", "SIGHUP"]) {
            process.once(signal, () => {
                at.stop();
                for (const run of stopped)
                    run();
                setTimeout(() => process.exit(130), 500);
            });
        }
        return await forwarded(process.argv.slice(2), at, stopped);
    }
    catch (error) {
        const said = error instanceof git_run_js_1.Refused ? error.message : "CrazyAgent did not answer this command. Look at the project before you run it again.";
        process.stderr.write(`fatal: ${said}\n`);
        return 128;
    }
}
void main().then((code) => (process.exitCode = code));
