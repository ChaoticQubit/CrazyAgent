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
exports.settingsWarning = settingsWarning;
const vscode = __importStar(require("vscode"));
const panel_js_1 = require("./panel.js");
const sides_js_1 = require("./sides.js");
const NAMED_MAX = 3;
const TOOLTIP = "IDE settings: changes how the IDE behaves in this project";
const settingsOf = (set) => set.open ? (set.files ?? []).filter((file) => file.marks.includes("settings")) : [];
function isSettings(uri, { sets, worktrees }) {
    const side = uri.scheme === sides_js_1.AFTER ? (0, sides_js_1.sideAt)(uri) : undefined;
    return sets.some((set) => settingsOf(set).some((file) => side ? side.id === set.id && side.path === file.path : uri.scheme === "file" && uri.path === `${worktrees}/${set.id}/${file.path}`));
}
function warning(set, files) {
    const named = files.slice(0, NAMED_MAX).map((file) => (0, panel_js_1.shownPath)(file.path)).join(", ").replaceAll("](", "] (");
    const more = files.length > NAMED_MAX ? ` and ${files.length - NAMED_MAX} more` : "";
    return `${set.name} changed IDE settings: ${named}${more}. Check them before you accept: they change how the IDE behaves in this project.`;
}
function settingsWarning(sets) {
    const changed = new vscode.EventEmitter();
    const warned = new Map();
    const provider = {
        onDidChangeFileDecorations: changed.event,
        provideFileDecoration: (uri) => {
            if (!isSettings(uri, sets.listing()))
                return undefined;
            const mark = new vscode.FileDecoration("!", TOOLTIP, new vscode.ThemeColor("list.warningForeground"));
            mark.propagate = true;
            return mark;
        },
    };
    const follow = () => {
        changed.fire(undefined);
        for (const set of sets.listing().sets) {
            const files = settingsOf(set);
            const now = JSON.stringify(files.map((file) => [file.path, file.content]));
            if (files.length === 0 || warned.get(set.id) === now)
                continue;
            warned.set(set.id, now);
            void vscode.window.showWarningMessage(warning(set, files));
        }
    };
    return [changed, vscode.window.registerFileDecorationProvider(provider), sets.onDidChange(follow)];
}
