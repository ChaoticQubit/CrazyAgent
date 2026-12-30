"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.Rejected = exports.Refused = void 0;
exports.desk = desk;
exports.waited = waited;
const node_child_process_1 = require("node:child_process");
const node_net_1 = require("node:net");
const WAIT_MS = 20_000;
const ELSEWHERE = [
    "GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES", "GIT_NAMESPACE",
];
const OWN = "CRAZYAGENT_IDE_GIT_";
const ALIASES_MAX = 10;
const LOST = "The editor is not connected to CrazyAgent. Close the editor and open it again.";
class Refused extends Error {
}
exports.Refused = Refused;
class Rejected extends Error {
}
exports.Rejected = Rejected;
function desk(env) {
    const said = ["SOCKET", "SECRET", "REAL", "SELF", "KIND", "LEAD"].map((name) => env[`${OWN}${name}`]);
    const [socket, secret, git, self, kind, lead] = said;
    if (!socket || !secret || !git || !self || !kind || !lead)
        throw new Refused(LOST);
    const followed = Number(env[`${OWN}ALIASES`] ?? 0) + 1;
    const own = Object.entries(env).filter(([name]) => !name.startsWith(OWN) && !ELSEWHERE.includes(name));
    const kept = Object.fromEntries(own);
    let child;
    const started = (program, args, its) => new Promise((done, fail) => {
        child = (0, node_child_process_1.spawn)(program, args, { env: its, stdio: "inherit" });
        child.on("error", fail);
        child.on("exit", (code, signal) => done(code ?? (signal === null ? 1 : 130)));
    });
    return {
        kind,
        lead: Number(lead),
        ask: async (name, args) => {
            const reply = await sent(socket, `${JSON.stringify({ secret, name, args })}\n`);
            if (reply.kind !== "ok")
                throw new Rejected(String(reply.code));
            const data = (reply.data ?? {});
            if (typeof data.refused === "string")
                throw new Refused(data.refused);
            return data;
        },
        run: (args, more = {}) => started(git, args, { ...kept, ...more }),
        again: async (args) => {
            if (!(followed <= ALIASES_MAX))
                throw new Refused("The editor does not follow an alias that leads to so many others.");
            return started(self, args, { ...env, [`${OWN}ALIASES`]: String(followed) });
        },
        told: (args, input) => {
            const options = { env: kept, encoding: "utf8", maxBuffer: 1 << 28 };
            const ran = typeof input === "number"
                ? (0, node_child_process_1.spawnSync)(git, args, { ...options, stdio: [input, "pipe", "inherit"] })
                : (0, node_child_process_1.spawnSync)(git, args, { ...options, input: input ?? "", stdio: ["pipe", "pipe", input === undefined ? "ignore" : "inherit"] });
            return ran.status === 0 ? ran.stdout : undefined;
        },
        stop: () => void child?.kill("SIGTERM"),
    };
}
function sent(socket, line) {
    return new Promise((resolve, reject) => {
        let held = "";
        const connection = (0, node_net_1.createConnection)(socket, () => connection.write(line));
        const fail = () => {
            connection.destroy();
            reject(new Refused(LOST));
        };
        connection.setEncoding("utf8");
        connection.setTimeout(WAIT_MS, fail);
        connection.on("error", fail);
        connection.on("data", (text) => (held += text));
        connection.on("close", () => {
            try {
                resolve(JSON.parse(held));
            }
            catch {
                fail();
            }
        });
    });
}
async function waited(desk, job) {
    for (;;) {
        const told = await desk.ask("git_wait", { job });
        if (told.done !== true)
            continue;
        const left = (told.left ?? {});
        if (typeof left.refused === "string")
            throw new Refused(left.refused);
        return left;
    }
}
