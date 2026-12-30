"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.doAsked = doAsked;
const PAUSE_MS = 250;
const AGAIN_MS = 5_000;
function isAsked(data) {
    const asked = data;
    return typeof asked?.ask === "number" && typeof asked.kind === "string";
}
function doAsked(call, doers) {
    if (!call)
        return [];
    let ended = false;
    let timer;
    const does = async (asked) => {
        const doer = doers.get(asked.kind);
        const done = doer === undefined ? false : await doer(asked).catch(() => false);
        await call("ide.answered", { ask: asked.ask, done });
    };
    const next = async () => {
        const began = Date.now();
        try {
            const reply = await call("ide.next", {});
            if (reply.kind !== "ok")
                return AGAIN_MS;
            if (!isAsked(reply.data))
                return Date.now() - began < PAUSE_MS ? PAUSE_MS : 0;
            void does(reply.data).catch(() => undefined);
            return 0;
        }
        catch {
            return AGAIN_MS;
        }
    };
    const listen = async () => {
        const pause = await next();
        if (!ended)
            timer = setTimeout(() => void listen(), pause);
    };
    void listen();
    return [
        {
            dispose: () => {
                ended = true;
                clearTimeout(timer);
            },
        },
    ];
}
