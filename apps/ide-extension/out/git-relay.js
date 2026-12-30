"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.gitRelay = gitRelay;
const node_crypto_1 = require("node:crypto");
const node_fs_1 = require("node:fs");
const node_net_1 = require("node:net");
const node_path_1 = require("node:path");
const NAMES = new Set(["git_begin", "git_keep", "git_drop", "git_end", "git_run", "git_wait", "git_stop"]);
const LINE_BYTES_MAX = 60 * 1024;
const WAIT_MS = 15_000;
const VARIABLES = ["SOCKET", "NODE", "FORWARD", "SECRET"];
function gitRelay(call, env) {
    const beside = env.CRAZYAGENT_IDE_SOCKET;
    if (!call || !beside || env.CRAZYAGENT_IDE_ACCESS === "full")
        return [];
    const secret = (0, node_crypto_1.randomBytes)(32).toString("hex");
    const place = (0, node_path_1.join)((0, node_path_1.dirname)(beside), `g${(0, node_crypto_1.randomBytes)(4).toString("hex")}`);
    const values = [place, process.execPath, (0, node_path_1.join)(__dirname, "git-forward.js"), secret];
    const named = (at) => `CRAZYAGENT_IDE_GIT_${VARIABLES[at]}`;
    const forget = () => VARIABLES.forEach((_, at) => delete env[named(at)]);
    const server = (0, node_net_1.createServer)((connection) => serve(connection, secret, call));
    server.on("error", forget);
    server.listen(place);
    values.forEach((value, at) => (env[named(at)] = value));
    return [{
            dispose: () => {
                forget();
                server.close();
                (0, node_fs_1.rmSync)(place, { force: true });
            },
        }];
}
function serve(connection, secret, call) {
    let held = "";
    connection.setEncoding("utf8");
    connection.setTimeout(WAIT_MS * 2, () => connection.destroy());
    connection.on("error", () => connection.destroy());
    connection.on("data", (text) => {
        held += text;
        if (Buffer.byteLength(held) > LINE_BYTES_MAX)
            return void connection.destroy();
        if (!held.endsWith("\n"))
            return;
        const line = held;
        held = "";
        void answer(line, secret, call).then((reply) => {
            if (reply === undefined)
                connection.destroy();
            else
                connection.end(`${JSON.stringify(reply)}\n`);
        });
    });
}
async function answer(line, secret, call) {
    let asked;
    try {
        asked = JSON.parse(line);
    }
    catch {
        return undefined;
    }
    const { name, args } = asked;
    if (typeof asked.secret !== "string" || !same(asked.secret, secret))
        return undefined;
    if (typeof name !== "string" || !NAMES.has(name) || typeof args !== "object" || args === null)
        return undefined;
    try {
        return await call(`ide.${name}`, args);
    }
    catch (error) {
        return { kind: "rejected", code: error instanceof Error ? error.message : "host_unanswered" };
    }
}
function same(one, other) {
    const [left, right] = [Buffer.from(one), Buffer.from(other)];
    return left.length === right.length && (0, node_crypto_1.timingSafeEqual)(left, right);
}
