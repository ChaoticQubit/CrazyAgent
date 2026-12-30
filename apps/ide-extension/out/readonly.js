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
exports.editAnywayCommand = editAnywayCommand;
const vscode = __importStar(require("vscode"));
const panel_js_1 = require("./panel.js");
const words_js_1 = require("./words.js");
const WORKTREE = /\/\.crazyagent\/worktrees\/([^/]+)$/;
const BUTTON = "Edit anyway";
const DETAIL = "Your edit becomes part of the agent's changes. The agent is not told.";
const UNREACHABLE = "The file stays read-only. CrazyAgent is not reachable.";
function placed(uri) {
    const folder = uri && vscode.workspace.getWorkspaceFolder(uri)?.uri.path;
    const agent = folder === undefined ? undefined : WORKTREE.exec(folder)?.[1];
    if (uri === undefined || folder === undefined || agent === undefined)
        return undefined;
    return { agent, path: uri.path.slice(folder.length + 1) };
}
async function question(call, file) {
    try {
        const reply = await call("ide.edit", file);
        if (reply.kind !== "ok")
            return { refused: `The file stays read-only. ${(0, words_js_1.refusal)(reply.code)}` };
        const { name, running } = reply.data;
        const whose = running ? `${(0, panel_js_1.plain)(name)} is running in this worktree.` : `This worktree belongs to ${(0, panel_js_1.plain)(name)}.`;
        return { ask: `${whose} Edit anyway?` };
    }
    catch {
        return { refused: UNREACHABLE };
    }
}
async function editAnyway(call) {
    const { showErrorMessage, showInformationMessage, showWarningMessage } = vscode.window;
    const active = () => vscode.window.activeTextEditor?.document.uri;
    const uri = active();
    const file = placed(uri);
    if (file === undefined) {
        await showInformationMessage("This file is not in an agent's worktree.");
        return;
    }
    const asked = await question(call, file);
    if ("refused" in asked) {
        await showErrorMessage(asked.refused);
        return;
    }
    const chosen = await showWarningMessage(asked.ask, { modal: true, detail: DETAIL }, BUTTON);
    if (chosen !== BUTTON || active()?.toString() !== uri?.toString())
        return;
    await vscode.commands.executeCommand("workbench.action.files.setActiveEditorWriteableInSession");
}
function editAnywayCommand(call) {
    if (!call)
        return [];
    return [vscode.commands.registerCommand("crazyagent.editAnyway", () => editAnyway(call))];
}
