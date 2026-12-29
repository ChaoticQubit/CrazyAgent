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
exports.agentsView = agentsView;
const vscode = __importStar(require("vscode"));
const panel_js_1 = require("./panel.js");
const POLL_MS = 5_000;
const TEXT_BYTES_MAX = 16 * 1024;
const UNREACHABLE = "CrazyAgent is not reachable.";
const UNCONFIRMED = "CrazyAgent could not confirm the agent got this message. Check its terminal before you send it again.";
function row(agent) {
    const messaged = agent.state === "running" && agent.terminal;
    return {
        id: agent.id,
        label: (0, panel_js_1.plain)(agent.name) || agent.id,
        detail: (0, panel_js_1.plain)(`${agent.harness}, ${agent.state}`),
        icon: new vscode.ThemeIcon(agent.state === "running" ? "sync" : "circle-outline"),
        menu: ["agent", messaged ? "message" : "", agent.worktree ? "worktree" : ""].filter(Boolean).join(" "),
        subject: agent,
    };
}
function grouped(agents) {
    const running = agents.filter((agent) => agent.state === "running");
    const ended = agents.filter((agent) => agent.state !== "running");
    return [["Running", running], ["Ended", ended]]
        .filter(([, members]) => members.length > 0)
        .map(([label, members]) => ({ id: `group:${label}`, label, children: members.map(row) }));
}
async function list(call) {
    if (!call)
        return { nodes: [], message: "Open this editor from CrazyAgent to see the project's agents." };
    try {
        const reply = await call("ide.agents", {});
        if (reply.kind !== "ok" || !Array.isArray(reply.data)) {
            const code = reply.kind === "ok" ? "host_reply_unreadable" : reply.code;
            return { nodes: [], message: `CrazyAgent could not list the agents (${(0, panel_js_1.plain)(code)}).` };
        }
        const agents = reply.data;
        return { nodes: grouped(agents), message: agents.length === 0 ? "No agents yet." : undefined };
    }
    catch {
        return { nodes: [], message: UNREACHABLE };
    }
}
function refusedText(value) {
    if (value.trim() === "")
        return "Type a message.";
    return Buffer.byteLength(value, "utf8") > TEXT_BYTES_MAX ? "The message is too long." : undefined;
}
async function message(call, node) {
    const text = await vscode.window.showInputBox({
        title: `Message ${node.label}`,
        prompt: "Typed into the agent's terminal, marked as written in the editor.",
        validateInput: refusedText,
    });
    if (text === undefined || refusedText(text) !== undefined)
        return;
    try {
        const reply = await call("ide.agent_message", { agent: node.id, text });
        if (reply.kind === "ok")
            void vscode.window.showInformationMessage(`Sent to ${node.label}.`);
        else
            void vscode.window.showWarningMessage(`CrazyAgent did not send the message (${(0, panel_js_1.plain)(reply.code)}).`);
    }
    catch (error) {
        const unsure = error.message === "host_unanswered";
        void vscode.window.showWarningMessage(unsure ? UNCONFIRMED : UNREACHABLE);
    }
}
async function reveal(node) {
    const path = node.subject?.worktree;
    if (!path)
        return;
    const folder = vscode.Uri.file(path);
    if (vscode.workspace.getWorkspaceFolder(folder)) {
        await vscode.commands.executeCommand("revealInExplorer", folder);
    }
    else {
        void vscode.window.showInformationMessage("This worktree is not a folder of this workspace.");
    }
}
function agentsView(call) {
    const { view, refresh, disposables } = (0, panel_js_1.panel)("crazyagent.agents", () => list(call));
    const timer = setInterval(() => {
        if (view.visible)
            void refresh();
    }, POLL_MS);
    void refresh();
    return [
        ...disposables,
        { dispose: () => clearInterval(timer) },
        view.onDidChangeVisibility(({ visible }) => {
            if (visible)
                void refresh();
        }),
        vscode.commands.registerCommand("crazyagent.agents.refresh", refresh),
        vscode.commands.registerCommand("crazyagent.agents.message", async (node) => {
            if (call && node?.subject)
                await message(call, node);
        }),
        vscode.commands.registerCommand("crazyagent.agents.worktree", async (node) => {
            if (node)
                await reveal(node);
        }),
    ];
}
