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
exports.changesView = changesView;
const vscode = __importStar(require("vscode"));
const panel_js_1 = require("./panel.js");
const SHOW = { command: "workbench.view.scm", title: "Show in Source Control" };
function row(set) {
    const count = `${set.total} ${set.total === 1 ? "file" : "files"}`;
    const detail = set.problem === null ? count : set.problem === "too_large" ? "too large to show here" : "could not be read";
    return { id: set.id, label: set.name, detail, icon: new vscode.ThemeIcon("git-pull-request-draft"), command: SHOW };
}
function shown(sets) {
    if (sets === undefined)
        return { nodes: [], message: "Open this editor from CrazyAgent to see the agents' changes." };
    const { sets: all, more, trouble, worktrees } = sets.listing();
    const groups = [
        ["Open", all.filter((set) => set.open)],
        ["Can restore", all.filter((set) => !set.open)],
    ];
    const nodes = groups
        .filter(([, members]) => members.length > 0)
        .map(([label, members]) => ({ id: `group:${label}`, label, children: members.map(row) }));
    const read = worktrees !== "";
    const none = read && nodes.length === 0 ? "No change sets waiting." : undefined;
    return { nodes, message: trouble ?? (more ? "More are on the Changes page." : none) };
}
function changesView(sets) {
    const { refresh, disposables } = (0, panel_js_1.panel)("crazyagent.changes", async () => shown(sets));
    void refresh();
    return [...disposables, ...(sets ? [sets.onDidChange(() => void refresh())] : [])];
}
