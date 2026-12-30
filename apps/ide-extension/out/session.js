"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.connectHost = connectHost;
const node_fs_1 = require("node:fs");
const wire_js_1 = require("./wire.js");
const SOCKET = "CRAZYAGENT_IDE_SOCKET";
const KEY_FILE = "CRAZYAGENT_IDE_CAPABILITY_FILE";
const KEPT = "crazyagent.session";
const TOKEN = /^[0-9a-f]{64}$/;
const ENDED = new Set(["ide_capability_refused", "ide_session_taken"]);
function connectHost(env, secrets, lost) {
    const socket = env[SOCKET];
    if (!socket)
        return undefined;
    let told = false;
    const tell = () => {
        if (told)
            return;
        told = true;
        lost();
    };
    const key = keyIn(env[KEY_FILE]);
    const session = key === undefined ? resumed(socket, secrets) : trade(socket, key, secrets);
    void session.then((held) => {
        if (held === undefined)
            tell();
    });
    return async (name, args) => {
        const held = await session;
        if (held === undefined)
            throw new Error("host_closed");
        const reply = await (0, wire_js_1.exchange)(socket, held, name, args);
        if (reply.kind === "rejected" && ENDED.has(reply.code))
            tell();
        return reply;
    };
}
function token(text) {
    return typeof text === "string" && TOKEN.test(text) ? Buffer.from(text, "hex") : undefined;
}
function keyIn(file) {
    try {
        return file ? token((0, node_fs_1.readFileSync)(file, "utf8")) : undefined;
    }
    catch {
        return undefined;
    }
}
async function resumed(socket, secrets) {
    const held = await kept(secrets);
    if (held !== undefined)
        await (0, wire_js_1.exchange)(socket, held, "ide.terminal_close_all", {}).catch(() => undefined);
    return held;
}
async function kept(secrets) {
    try {
        return token(await secrets.get(KEPT));
    }
    catch {
        return undefined;
    }
}
async function trade(socket, key, secrets) {
    try {
        const reply = await (0, wire_js_1.exchange)(socket, key, "ide.session", {});
        if (reply.kind !== "ok")
            return undefined;
        const session = token(reply.data?.token);
        if (session !== undefined) {
            await Promise.resolve(secrets.store(KEPT, session.toString("hex"))).catch(() => undefined);
        }
        return session;
    }
    catch {
        return undefined;
    }
}
