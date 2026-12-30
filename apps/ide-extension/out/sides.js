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
exports.AFTER = exports.BEFORE = void 0;
exports.sideOf = sideOf;
exports.sideAt = sideAt;
exports.sideDocuments = sideDocuments;
const vscode = __importStar(require("vscode"));
const panel_js_1 = require("./panel.js");
const words_js_1 = require("./words.js");
exports.BEFORE = "crazyagent-before";
exports.AFTER = "crazyagent-after";
const SIDES = [[exports.BEFORE, "before"], [exports.AFTER, "after"]];
const PAGES_MAX = 512;
const UNREACHABLE = "CrazyAgent is not reachable.";
function sideOf(scheme, set, file) {
    const path = scheme === exports.BEFORE ? (file.old_path ?? file.path) : file.path;
    const query = JSON.stringify([set.id, set.head, file.path]);
    return vscode.Uri.from({ scheme, path: `/${(0, panel_js_1.shownPath)(path)}`, query });
}
function sideAt(uri) {
    if (uri.scheme !== exports.BEFORE && uri.scheme !== exports.AFTER)
        return undefined;
    try {
        const parts = JSON.parse(uri.query);
        if (!Array.isArray(parts) || parts.length !== 3 || !parts.every((part) => typeof part === "string"))
            return undefined;
        const [id, head, path] = parts;
        return { id, head, path };
    }
    catch {
        return undefined;
    }
}
async function textOf(call, side, of) {
    let text = "";
    let page = 0;
    while (page !== null) {
        const reply = await call("ide.change_text", { ...of, side, page }).catch(() => undefined);
        if (reply === undefined)
            throw new Error(UNREACHABLE);
        if (reply.kind !== "ok")
            throw new Error((0, words_js_1.refusal)(reply.code));
        const data = reply.data;
        text += data.text;
        page = data.next;
        if (page !== null && page >= PAGES_MAX)
            throw new Error((0, words_js_1.refusal)("ide_change_unread"));
    }
    return text;
}
function sideDocuments(call, asked, served) {
    return SIDES.map(([scheme, side]) => vscode.workspace.registerTextDocumentContentProvider(scheme, {
        provideTextDocumentContent: (uri) => {
            const of = sideAt(uri);
            if (of === undefined)
                throw new Error((0, words_js_1.refusal)("ide_change_unknown"));
            asked(uri);
            return textOf(call, side, of).then((text) => {
                served(uri);
                return text;
            });
        },
    }));
}
