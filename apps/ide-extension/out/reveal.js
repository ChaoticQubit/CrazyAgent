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
exports.reveal = reveal;
const vscode = __importStar(require("vscode"));
async function reveal({ path, line }) {
    if (typeof path !== "string")
        return false;
    if (line !== undefined && !(typeof line === "number" && Number.isSafeInteger(line) && line >= 1))
        return false;
    const target = vscode.Uri.file(path);
    if (vscode.workspace.getWorkspaceFolder(target) === undefined)
        return false;
    const { type } = await vscode.workspace.fs.stat(target);
    const { executeCommand } = vscode.commands;
    if (type & vscode.FileType.Directory)
        await executeCommand("revealInExplorer", target);
    else {
        const at = line === undefined ? {} : { selection: new vscode.Range(line - 1, 0, line - 1, 0) };
        await executeCommand("vscode.open", target, { preview: false, ...at });
    }
    return true;
}
