"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.reached = reached;
const node_fs_1 = require("node:fs");
const node_path_1 = require("node:path");
const git_index_js_1 = require("./git-index.js");
const git_run_js_1 = require("./git-run.js");
const HAVE_MAX = 1000;
const HARMLESS = "user.useConfigOnly=true";
const REBASE = "Your branch and the remote one both have new commits, and the editor cannot rebase. Use your own terminal.";
const NOWHERE = "CrazyAgent did not say where it left what came from the remote, so nothing was taken over. Try again.";
async function reached(desk, lead, args, stopped) {
    lead.forEach((word, at) => {
        const plain = word === "-C" || lead[at - 1] === "-C" || word === HARMLESS || (word === "-c" && lead[at + 1] === HARMLESS);
        if (!plain)
            throw new git_run_js_1.Refused(`The editor does not run git with \`${word}\` here. Use your own terminal.`);
    });
    const at = lead.filter((word, index) => word === "-C" || lead[index - 1] === "-C");
    const words = args.slice(lead.length);
    const pull = words[0] === "pull" ? pulled(desk, at, words) : undefined;
    const folder = desk.told([...at, "rev-parse", "--show-toplevel"])?.trimEnd();
    if (!folder)
        throw new git_run_js_1.Refused("The editor cannot use git in this folder. Use your own terminal.");
    const listed = desk.told([...at, "for-each-ref", "--sort=-creatordate", `--count=${HAVE_MAX}`, "--format=%(objectname)"]);
    const have = [...new Set((listed ?? "").split("\n").filter(Boolean))];
    const { job } = await desk.ask("git_run", { args: pull?.words ?? words, folder, have });
    stopped.push(() => void desk.ask("git_stop", { job }).catch(() => undefined));
    const left = await (0, git_run_js_1.waited)(desk, job);
    const { folder: came } = left;
    if (typeof came !== "string" || !(0, node_path_1.isAbsolute)(came))
        throw new git_run_js_1.Refused(NOWHERE);
    try {
        if (typeof left.said === "string" && left.said !== "")
            process.stderr.write(`${left.said}\n`);
        taken(desk, at, came, words.includes("--prune") || words.includes("-p"));
    }
    finally {
        (0, node_fs_1.rmSync)(came, { recursive: true, force: true });
    }
    const code = Number(left.code);
    if (code !== 0 || pull === undefined)
        return code;
    if (!pull.rebase)
        return (0, git_index_js_1.staged)(desk, at, [...at, "merge", "--no-edit", ...pull.merge, "@{upstream}"], stopped);
    const apart = desk.told([...at, "merge-base", "--is-ancestor", "HEAD", "@{upstream}"]) === undefined;
    if (apart && desk.told([...at, "merge-base", "--is-ancestor", "@{upstream}", "HEAD"]) === undefined)
        throw new git_run_js_1.Refused(REBASE);
    return apart ? 0 : (0, git_index_js_1.staged)(desk, at, [...at, "merge", "--ff-only", ...pull.merge, "@{upstream}"], stopped);
}
function pulled(desk, at, words) {
    const said = (...options) => options.some((option) => words.includes(option));
    const set = (name) => desk.told([...at, "config", "--get", name])?.trim() ?? "";
    const branch = desk.told([...at, "symbolic-ref", "--short", "-q", "HEAD"])?.trim() ?? "";
    const wanted = set(`branch.${branch}.rebase`) || set("pull.rebase");
    const own = new Set(["-r", "--rebase", "--no-rebase", "--ff-only", "--ff", "--autostash"]);
    const merge = said("--autostash") ? ["--autostash"] : [];
    if (said("--ff-only") || (!said("--ff", "--no-rebase") && set("pull.ff") === "only"))
        merge.push("--ff-only");
    return {
        words: words.filter((word) => !own.has(word)),
        merge,
        rebase: said("-r", "--rebase") || (!said("--no-rebase") && wanted !== "" && wanted !== "false"),
    };
}
function taken(desk, at, folder, prune) {
    const names = (0, node_fs_1.readdirSync)(folder);
    for (const name of names.filter((name) => /^pack-\d+$/.test(name))) {
        const file = (0, node_fs_1.openSync)((0, node_path_1.join)(folder, name), "r");
        try {
            if (empty(file))
                continue;
            if (desk.told([...at, "index-pack", "--stdin"], file) === undefined)
                throw new git_run_js_1.Refused("what came from the remote could not be stored");
        }
        finally {
            (0, node_fs_1.closeSync)(file);
        }
    }
    if (!names.includes("refs"))
        return;
    const lines = (0, node_fs_1.readFileSync)((0, node_path_1.join)(folder, "refs"), "utf8").split("\n").filter(Boolean).map((line) => line.split(" "));
    const known = new Map((desk.told([...at, "for-each-ref", "--format=%(refname) %(objectname)"]) ?? "")
        .split("\n").filter(Boolean).map((line) => line.split(" ")));
    const there = new Set(lines.map(([, name]) => name));
    const whole = lines.filter(([id]) => id === "all").map(([, start]) => start);
    const lost = [...known.keys()].filter((name) => whole.some((start) => name.startsWith(start) && name !== `${start}HEAD`) && !there.has(name));
    if (prune && lost.length > 0)
        changed(desk, at, lost.map((name) => `delete ${name}`));
    const news = lines.filter(([id, name]) => id !== "all" && known.get(name) !== id);
    const fresh = news.filter(([, name]) => !name?.startsWith("refs/tags/") || !known.has(name));
    if (fresh.length > 0)
        changed(desk, at, fresh.map(([id, name]) => `update ${name} ${id}`));
}
function empty(file) {
    const head = Buffer.alloc(12);
    return (0, node_fs_1.readSync)(file, head, 0, 12, 0) < 12 || head.readUInt32BE(8) === 0;
}
function changed(desk, at, lines) {
    const done = desk.told([...at, "update-ref", "--no-deref", "-m", "editor", "--stdin"], `${lines.join("\n")}\n`);
    if (done === undefined)
        throw new git_run_js_1.Refused("the branches of the remote could not be updated");
}
