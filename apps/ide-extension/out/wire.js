"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.exchange = exchange;
const node_net_1 = require("node:net");
const HELLO = Buffer.from("CAI1\0", "latin1");
const FRAME_BYTES_MAX = 64 * 1024;
const WAIT_MS = 15_000;
function exchange(socket, token, name, args) {
    return new Promise((resolve, reject) => {
        const body = Buffer.from(JSON.stringify({ name, args }), "utf8");
        const length = Buffer.alloc(4);
        length.writeUInt32BE(body.length);
        let sent = false;
        let held = Buffer.alloc(0);
        const connection = (0, node_net_1.createConnection)(socket);
        const fail = () => {
            connection.destroy();
            reject(new Error(sent ? "host_unanswered" : "host_unreachable"));
        };
        connection.setTimeout(WAIT_MS, fail);
        connection.on("error", fail);
        connection.on("close", fail);
        connection.on("connect", () => {
            sent = true;
            connection.write(Buffer.concat([HELLO, token, length, body]));
        });
        connection.on("data", (chunk) => {
            held = Buffer.concat([held, chunk]);
            if (held.length < 4)
                return;
            const size = held.readUInt32BE(0);
            if (size > FRAME_BYTES_MAX)
                return fail();
            if (held.length < 4 + size)
                return;
            const reply = readReply(held.subarray(4, 4 + size));
            if (reply === undefined)
                return fail();
            resolve(reply);
            connection.destroy();
        });
    });
}
function readReply(body) {
    try {
        const reply = JSON.parse(body.toString("utf8"));
        if (reply.kind === "ok")
            return { kind: "ok", data: reply.data };
        if (reply.kind === "rejected" && typeof reply.code === "string")
            return { kind: "rejected", code: reply.code };
    }
    catch {
        return undefined;
    }
    return undefined;
}
