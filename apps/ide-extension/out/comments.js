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
exports.changeComments = changeComments;
const vscode = __importStar(require("vscode"));
const sides_js_1 = require("./sides.js");
const words_js_1 = require("./words.js");
const ID = "crazyagent.comments";
const TEXT_BYTES_MAX = 2048;
const QUOTED_CHARS = 200;
const TOO_LONG = "Not sent. Write a comment of up to 2048 bytes.";
const UNSURE = "CrazyAgent could not confirm the agent got this comment. Check its terminal before you send it again.";
function placed(uri, { sets, worktrees }) {
    let id;
    let path;
    let head;
    if (uri.scheme === sides_js_1.AFTER) {
        ({ id, path, head } = (0, sides_js_1.sideAt)(uri) ?? {});
    }
    else if (uri.scheme === "file" && worktrees !== "" && uri.path.startsWith(`${worktrees}/`)) {
        const inside = uri.path.slice(worktrees.length + 1);
        const cut = inside.indexOf("/");
        [id, path] = [inside.slice(0, cut), inside.slice(cut + 1)];
    }
    const set = sets.find((one) => one.id === id && one.open && (head === undefined || one.head === head));
    const file = set?.files?.find((one) => one.path === path);
    if (set === undefined || file === undefined || !file.named)
        return undefined;
    return file.kind === "text" && file.status !== "deleted" ? { set, file } : undefined;
}
function reads(uri, line) {
    const open = vscode.workspace.textDocuments.find((one) => one.uri.toString() === uri.toString());
    if (open === undefined || line > open.lineCount)
        return "";
    return Array.from(open.lineAt(line - 1).text).slice(0, QUOTED_CHARS).join("");
}
function changeComments(call, sets) {
    const control = vscode.comments.createCommentController(ID, "Comment for the agent");
    control.options = { prompt: "Comment for the agent", placeHolder: "The agent reads it with the file and the line" };
    control.commentingRangeProvider = {
        provideCommentingRanges: (document) => placed(document.uri, sets.listing()) ? [new vscode.Range(0, 0, Math.max(document.lineCount - 1, 0), 0)] : [],
    };
    const threads = new Map();
    const sending = new WeakSet();
    const show = (thread, text, sent) => {
        const body = new vscode.MarkdownString();
        body.appendText(text);
        const label = sent ? "Sent" : "Not sent";
        thread.comments = [{ body, mode: vscode.CommentMode.Preview, author: { name: "You" }, label }];
        thread.canReply = !sent;
    };
    const send = async ({ thread, text }) => {
        if (sending.has(thread))
            return;
        const { showInformationMessage, showWarningMessage } = vscode.window;
        const at = placed(thread.uri, sets.listing());
        const line = (thread.range?.start.line ?? 0) + 1;
        if (text.trim() === "" || Buffer.byteLength(text) > TEXT_BYTES_MAX || at === undefined) {
            if (text.trim() !== "")
                show(thread, text, false);
            await showWarningMessage(at === undefined ? `Not sent. ${(0, words_js_1.refusal)("ide_changes_moved")}` : TOO_LONG);
            return;
        }
        threads.set(thread, at.set.id);
        sending.add(thread);
        const { set: { id, head }, file: { path } } = at;
        const asked = { id, head, path, line, quoted: reads(thread.uri, line), text };
        const reply = await call("ide.change_comment", asked).catch(() => undefined);
        sending.delete(thread);
        show(thread, text, reply?.kind === "ok");
        if (reply?.kind === "ok")
            await showInformationMessage(`Sent to ${at.set.name} with its file and line.`);
        else if (reply === undefined || reply.code === "agents_message_unconfirmed")
            await showWarningMessage(UNSURE);
        else
            await showWarningMessage(`Not sent. ${(0, words_js_1.refusal)(reply.code)}`);
    };
    const follow = () => {
        const { sets: all, trouble } = sets.listing();
        if (trouble !== undefined)
            return;
        const open = new Set(all.filter((set) => set.open).map((set) => set.id));
        for (const [thread, id] of threads) {
            if (open.has(id))
                continue;
            thread.dispose();
            threads.delete(thread);
        }
    };
    return [control, sets.onDidChange(follow), vscode.commands.registerCommand("crazyagent.comments.send", send)];
}
