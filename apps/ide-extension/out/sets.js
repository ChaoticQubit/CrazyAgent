"use strict";
var __createBinding = (this && this.__createBinding) || (Object.create ? (function(o, m, k, k2) {
    if (k2 === undefined) k2 = k;
    var desc = Object.getOwnPropertyDescriptor(m, k);
    if (!desc || ("get" in desc ? !m.__esModule : desc.writable || desc.configurable)) {
      desc = { enumerable: true, get: function() { return m[k]; } };
    }
    Object.defineProperty(o, k2, desc);
}) : (function(o, m, k, k2) {
    if (k2 === undefined) k2 = k;
    o[k2] = m[k];
}));
var __setModuleDefault = (this && this.__setModuleDefault) || (Object.create ? (function(o, v) {
    Object.defineProperty(o, "default", { enumerable: true, value: v });
}) : function(o, v) {
    o["default"] = v;
});
var __importStar = (this && this.__importStar) || (function () {
    var ownKeys = function(o) {
        ownKeys = Object.getOwnPropertyNames || function (o) {
            var ar = [];
            for (var k in o) if (Object.prototype.hasOwnProperty.call(o, k)) ar[ar.length] = k;
            return ar;
        };
        return ownKeys(o);
    };
    return function (mod) {
        if (mod && mod.__esModule) return mod;
        var result = {};
        if (mod != null) for (var k = ownKeys(mod), i = 0; i < k.length; i++) if (k[i] !== "default") __createBinding(result, mod, k[i]);
        __setModuleDefault(result, mod);
        return result;
    };
})();
Object.defineProperty(exports, "__esModule", { value: true });
exports.changeSets = changeSets;
const vscode = __importStar(require("vscode"));
const panel_js_1 = require("./panel.js");
const words_js_1 = require("./words.js");
const POLL_MS = 5_000;
const PAGES_MAX = 64;
const UNREACHABLE = "The changes come back when CrazyAgent is running again.";
async function filesOf(call, { id, head }) {
    const files = [];
    let after = 0;
    for (let page = 0; after !== null; page += 1) {
        const reply = page < PAGES_MAX ? await call("ide.change_files", { id, head, after }) : undefined;
        if (reply?.kind !== "ok")
            return undefined;
        const data = reply.data;
        files.push(...data.files);
        after = data.next;
    }
    return files;
}
function changeSets(call) {
    const changed = new vscode.EventEmitter();
    let listing = { sets: [], worktrees: "", more: false, whole: false, reading: true };
    let shown = "";
    let work;
    let again = false;
    let look = false;
    const take = (next) => {
        const text = JSON.stringify(next);
        if (text === shown)
            return;
        shown = text;
        listing = next;
        changed.fire();
    };
    const read = async (anew) => {
        const reply = await call("ide.changes", { anew });
        if (reply.kind !== "ok") {
            if (reply.code !== "ide_changes_too_many")
                take({ ...listing, sets: [], more: false, reading: false, trouble: (0, words_js_1.refusal)(reply.code) });
            return;
        }
        const { sets, worktrees, more, reading } = reply.data;
        const known = new Map(listing.sets.map((set) => [`${set.id} ${set.head}`, set.files]));
        const next = [];
        for (const row of sets) {
            const readable = row.head !== null && row.problem === null;
            const files = readable ? (known.get(`${row.id} ${row.head}`) ?? (await filesOf(call, row))) : undefined;
            next.push({ ...row, name: (0, panel_js_1.plain)(row.name) || row.id, target: (0, panel_js_1.plain)(row.target), files });
        }
        take({ sets: next, worktrees, more, whole: !more && !reading, reading: reading && next.length === 0 });
    };
    const refresh = (anew = false) => {
        again = true;
        look ||= anew;
        work ??= (async () => {
            try {
                while (again) {
                    const now = look;
                    again = look = false;
                    await read(now).catch(() => take({ ...listing, sets: [], more: false, reading: false, trouble: UNREACHABLE }));
                }
            }
            finally {
                work = undefined;
            }
        })();
        return work;
    };
    const timer = setInterval(() => void refresh(), POLL_MS);
    void refresh();
    return {
        listing: () => listing,
        onDidChange: changed.event,
        refresh,
        dispose: () => {
            clearInterval(timer);
            changed.dispose();
        },
    };
}
