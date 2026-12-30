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
exports.reportUnsaved = reportUnsaved;
const vscode = __importStar(require("vscode"));
const AGAIN_MS = 5_000;
function anyUnsaved() {
    const { tabGroups } = vscode.window;
    return (tabGroups.all.some(({ tabs }) => tabs.some((tab) => tab.isDirty)) ||
        vscode.workspace.textDocuments.some((document) => document.isDirty));
}
function reportUnsaved(call) {
    if (!call)
        return [];
    let taken;
    let sending = false;
    const report = async () => {
        if (sending)
            return;
        sending = true;
        try {
            for (let now = anyUnsaved(); now !== taken; now = anyUnsaved()) {
                const reply = await call("ide.unsaved", { unsaved: now });
                if (reply.kind !== "ok")
                    break;
                taken = now;
            }
        }
        catch {
            taken = undefined;
        }
        finally {
            sending = false;
        }
    };
    const again = setInterval(() => {
        taken = undefined;
        void report();
    }, AGAIN_MS);
    void report();
    const { tabGroups } = vscode.window;
    const { onDidChangeTextDocument, onDidSaveTextDocument, onDidCloseTextDocument } = vscode.workspace;
    return [
        { dispose: () => clearInterval(again) },
        tabGroups.onDidChangeTabs(report),
        tabGroups.onDidChangeTabGroups(report),
        onDidChangeTextDocument(report),
        onDidSaveTextDocument(report),
        onDidCloseTextDocument(report),
    ];
}
