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
exports.readState = readState;
exports.servedSides = servedSides;
exports.oldDiffs = oldDiffs;
const vscode = __importStar(require("vscode"));
const sides_js_1 = require("./sides.js");
const OLD = "This diff is old. Newer changes are waiting.";
const KEPT = "crazyagent.read";
const SETS_MAX = 64;
const BYTES_MAX = 256 * 1024;
const mark = (file) => JSON.stringify([file.status, file.old_path, file.kind, file.marks, file.content]);
const marked = (set) => new Map(set.files?.map((file) => [file.path, mark(file)]));
function differs(seen, set) {
    const now = marked(set);
    const files = set.files?.filter((file) => seen.files.get(file.path) !== now.get(file.path)) ?? [];
    return { files, gone: set.files === undefined ? [] : [...seen.files.keys()].filter((path) => !now.has(path)) };
}
function settle(seen, set) {
    const left = differs(seen, set);
    if (set.files !== undefined && left.files.length === 0 && left.gone.length === 0)
        seen.head = set.head;
}
function kept(held) {
    let room = BYTES_MAX;
    return [...held].reverse().slice(0, SETS_MAX).map(([id, { head, files }]) => {
        const all = [...files];
        const size = Buffer.byteLength(JSON.stringify(all));
        if (size > room)
            return [id, head, []];
        room -= size;
        return [id, head, all];
    });
}
function readState(memento) {
    const held = new Map([...memento.get(KEPT, [])].reverse().map(([id, head, files]) => [id, { head, files: new Map(files) }]));
    const keep = () => void memento.update(KEPT, kept(held));
    return {
        opened(set, file) {
            const seen = held.get(set.id) ?? { head: set.head, files: marked(set) };
            if (seen.head !== set.head) {
                seen.files.set(file.path, mark(file));
                settle(seen, set);
            }
            held.delete(set.id);
            held.set(set.id, seen);
            keep();
        },
        newer(set) {
            const seen = held.get(set.id);
            return seen !== undefined && seen.head !== set.head;
        },
        unread(set) {
            const seen = held.get(set.id);
            return seen === undefined ? { files: [], gone: [] } : differs(seen, set);
        },
        told(set, gone) {
            const seen = held.get(set.id);
            if (seen === undefined)
                return;
            for (const path of gone)
                seen.files.delete(path);
            settle(seen, set);
            keep();
        },
        forget(id) {
            if (held.delete(id))
                keep();
        },
        only(ids) {
            const gone = [...held.keys()].filter((id) => !ids.has(id));
            for (const id of gone)
                held.delete(id);
            if (gone.length > 0)
                keep();
        },
    };
}
function servedSides() {
    const served = new Set();
    const waiting = new Map();
    const settleAll = () => {
        for (const [key, one] of waiting) {
            if (!one.sides.every((side) => served.has(side)))
                continue;
            waiting.delete(key);
            one.run();
        }
    };
    return {
        took(uri) {
            served.add(uri.toString());
            settleAll();
        },
        when(uris, run) {
            const sides = uris.map((uri) => uri.toString());
            waiting.set(sides.join("\n"), { sides, run });
            settleAll();
        },
    };
}
function oldDiffs() {
    let control;
    const sides = new Map();
    const drop = (key) => {
        sides.get(key)?.thread?.dispose();
        sides.delete(key);
    };
    const closing = vscode.workspace.onDidCloseTextDocument((document) => drop(document.uri.toString()));
    return {
        add(uri) {
            if (!sides.has(uri.toString()))
                sides.set(uri.toString(), { uri });
        },
        follow(sets, whole) {
            for (const [key, side] of sides) {
                const of = (0, sides_js_1.sideAt)(side.uri);
                const set = sets.find((one) => one.id === of?.id);
                if (set === undefined) {
                    if (whole)
                        drop(key);
                    continue;
                }
                const paired = side.uri.scheme === sides_js_1.BEFORE &&
                    [...sides.values()].some(({ uri }) => uri.scheme === sides_js_1.AFTER && uri.query === side.uri.query);
                const old = set.head !== of?.head && !paired;
                if (old && side.thread === undefined) {
                    const note = { body: OLD, mode: vscode.CommentMode.Preview, author: { name: "CrazyAgent" } };
                    control ??= vscode.comments.createCommentController("crazyagent.old", "CrazyAgent changes");
                    side.thread = control.createCommentThread(side.uri, new vscode.Range(0, 0, 0, 0), [note]);
                    side.thread.canReply = false;
                    side.thread.collapsibleState = vscode.CommentThreadCollapsibleState.Expanded;
                }
                else if (!old && side.thread !== undefined) {
                    side.thread.dispose();
                    side.thread = undefined;
                }
            }
        },
        dispose: () => {
            closing.dispose();
            control?.dispose();
        },
    };
}
