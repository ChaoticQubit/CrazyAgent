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
exports.plain = plain;
exports.shownPath = shownPath;
exports.panel = panel;
const vscode = __importStar(require("vscode"));
const CHARS_MAX = 80;
const HIDDEN = /[\p{Cc}\p{Cf}\u{2028}\u{2029}]+/gu;
function plain(text) {
    const line = text.replace(HIDDEN, " ").replace(/\s+/g, " ").replaceAll("](", "] (").replaceAll("$(", "$ (").trim();
    return [...line].slice(0, CHARS_MAX).join("");
}
function shownPath(path) {
    return path.replace(HIDDEN, "\u{fffd}");
}
function item(node) {
    const { Expanded, None } = vscode.TreeItemCollapsibleState;
    const made = new vscode.TreeItem(node.label, node.children ? Expanded : None);
    made.id = node.id;
    made.description = node.detail;
    made.iconPath = node.icon;
    made.contextValue = node.menu;
    made.command = node.command;
    if (node.file) {
        made.resourceUri = node.file;
        made.command = { command: "vscode.open", title: "Open", arguments: [node.file] };
    }
    return made;
}
function panel(id, read) {
    const changed = new vscode.EventEmitter();
    let nodes = [];
    const view = vscode.window.createTreeView(id, {
        treeDataProvider: {
            onDidChangeTreeData: changed.event,
            getChildren: (node) => (node ? (node.children ?? []) : nodes),
            getTreeItem: item,
        },
    });
    let running = false;
    let stale = false;
    const refresh = async () => {
        stale = true;
        if (running)
            return;
        running = true;
        try {
            while (stale) {
                stale = false;
                const shown = await read();
                nodes = shown.nodes;
                view.message = shown.message;
                changed.fire();
            }
        }
        finally {
            running = false;
        }
    };
    return { view, refresh, disposables: [view, changed] };
}
