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
exports.contextView = contextView;
const vscode = __importStar(require("vscode"));
const panel_js_1 = require("./panel.js");
function projectFolder() {
    const folders = vscode.workspace.workspaceFolders ?? [];
    const found = folders.find((folder) => folder.name === "Project") ?? folders[0];
    return found?.uri.scheme === "file" ? found.uri : undefined;
}
async function kind(path) {
    try {
        return (await vscode.workspace.fs.stat(path)).type;
    }
    catch {
        return undefined;
    }
}
async function files(folder) {
    if ((await kind(folder)) !== vscode.FileType.Directory)
        return [];
    const entries = await vscode.workspace.fs.readDirectory(folder);
    return entries
        .filter(([name, type]) => type === vscode.FileType.File && !name.startsWith("."))
        .map(([name]) => name)
        .sort((one, other) => one.localeCompare(other))
        .map((name) => {
        const file = vscode.Uri.joinPath(folder, name);
        return { id: file.fsPath, label: (0, panel_js_1.plain)(name), icon: vscode.ThemeIcon.File, file };
    });
}
async function list() {
    const project = projectFolder();
    if (!project)
        return { nodes: [], message: "Open the project's workspace to see its brief and documents." };
    const own = (await kind(vscode.Uri.joinPath(project, ".crazyagent"))) === vscode.FileType.Directory;
    const base = vscode.Uri.joinPath(project, ...(own ? [".crazyagent", "context"] : ["context"]));
    const nodes = [];
    if ((await kind(base)) === vscode.FileType.Directory) {
        const brief = vscode.Uri.joinPath(base, "brief.md");
        if ((await kind(brief)) === vscode.FileType.File) {
            nodes.push({ id: brief.fsPath, label: "Brief", detail: "brief.md", icon: vscode.ThemeIcon.File, file: brief });
        }
        for (const [label, name] of [["Documents", "documents"], ["Research", "research"]]) {
            const children = await files(vscode.Uri.joinPath(base, name));
            if (children.length > 0)
                nodes.push({ id: `group:${name}`, label, children });
        }
    }
    return { nodes, message: nodes.length === 0 ? "No brief or documents yet." : undefined };
}
function contextView() {
    const { view, refresh, disposables } = (0, panel_js_1.panel)("crazyagent.context", list);
    const project = projectFolder();
    const watched = [];
    if (project) {
        const pattern = new vscode.RelativePattern(project, "{context,.crazyagent/context}/**");
        const watcher = vscode.workspace.createFileSystemWatcher(pattern);
        watched.push(watcher, watcher.onDidCreate(() => void refresh()), watcher.onDidDelete(() => void refresh()));
    }
    void refresh();
    return [
        ...disposables,
        ...watched,
        view.onDidChangeVisibility(({ visible }) => {
            if (visible)
                void refresh();
        }),
        vscode.workspace.onDidChangeWorkspaceFolders(() => void refresh()),
        vscode.commands.registerCommand("crazyagent.context.refresh", refresh),
    ];
}
