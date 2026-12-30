"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
const git_index_js_1 = require("./git-index.js");
const git_remote_js_1 = require("./git-remote.js");
const git_run_js_1 = require("./git-run.js");
const OWN_TERMINAL = "Use your own terminal.";
async function forwarded(args, at, stopped) {
    const [lead, name = "", rest] = [args.slice(0, at.lead), args[at.lead], args.slice(at.lead + 1)];
    if (at.kind === "remote")
        return (0, git_remote_js_1.reached)(at, lead, args, stopped);
    if (at.kind !== "local")
        return at.again([...lead, ...meant(at, lead, name), ...rest]);
    if (name === "add" && rest.some((word) => word === "-N" || word === "--intent-to-add")) {
        throw new git_run_js_1.Refused("The editor cannot mark a new file without staging it. Stage the file instead.");
    }
    return (0, git_index_js_1.staged)(at, lead, args, stopped);
}
function meant(at, lead, name) {
    const set = (key) => at.told([...lead, "config", "--get", key])?.replace(/\n$/, "");
    const value = set(`alias.${name}`) ?? set(`alias.${name}.command`);
    if (value === undefined)
        throw new git_run_js_1.Refused(`The editor does not run git ${name}. ${OWN_TERMINAL}`);
    if (value.startsWith("!"))
        throw new git_run_js_1.Refused(`The editor does not run git ${name}, an alias that starts a program. ${OWN_TERMINAL}`);
    const words = split(value);
    if (words.length === 0)
        throw new git_run_js_1.Refused(`The editor cannot read what the alias ${name} stands for. ${OWN_TERMINAL}`);
    return words;
}
function split(text) {
    const words = [];
    let [word, quote] = [undefined, ""];
    for (let at = 0; at < text.length; at += 1) {
        const mark = text[at];
        if (quote === "" && /\s/.test(mark)) {
            if (word !== undefined)
                words.push(word);
            word = undefined;
            continue;
        }
        word ??= "";
        if (mark === quote)
            quote = "";
        else if (quote === "" && (mark === '"' || mark === "'"))
            quote = mark;
        else if (mark !== "\\" || quote === "'")
            word += mark;
        else if (at + 1 === text.length)
            return [];
        else
            word += text[(at += 1)];
    }
    if (word !== undefined)
        words.push(word);
    return quote === "" ? words : [];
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
