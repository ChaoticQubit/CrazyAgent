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
const words_js_1 = require("./words.js");
const POLL_MS = 5_000;
const TEXT_BYTES_MAX = 16 * 1024;
const LINES_MAX = 256;
const UNREACHABLE = "CrazyAgent is not reachable.";
const UNCONFIRMED = "CrazyAgent could not confirm the agent got this message. Check its terminal before you send it again.";
const NOT_LISTED = "This agent's folder is not in the editor yet. Go to another tab of the project and come back to add it.";
const shownName = (agent) => (0, panel_js_1.plain)(agent.name) || agent.id;
function row(agent) {
    const messaged = agent.state === "running";
    return {
        id: agent.id,
        label: shownName(agent),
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
            return { nodes: [], message: `The agents could not be listed. ${(0, words_js_1.refusal)(code)}` };
        }
        const agents = reply.data;
        return { nodes: grouped(agents), message: agents.length === 0 ? "No agents yet." : undefined };
    }
    catch {
        return { nodes: [], message: UNREACHABLE };
    }
}
const LIMITS = [
    [(text) => text.trim() !== "", "Type a message."],
    [(text) => Buffer.byteLength(text) <= TEXT_BYTES_MAX, "The message is too long."],
    [(text) => text.replace(/\r?\n$/, "").split("\n").length <= LINES_MAX, "The message has too many lines."],
];
const problem = (text) => LIMITS.find(([holds]) => !holds(text))?.[1];
async function delivered(call, agent, text) {
    let answer;
    try {
        answer = await call("ide.agent_message", { agent: agent.id, text });
    }
    catch (error) {
        return [false, error instanceof Error && error.message === "host_unanswered" ? UNCONFIRMED : UNREACHABLE];
    }
    if (answer.kind === "ok")
        return [true, `Sent to ${shownName(agent)}.`];
    if (answer.code === "agents_message_unconfirmed")
        return [false, UNCONFIRMED];
    return [false, `Not sent. ${(0, words_js_1.refusal)(answer.code)}`];
}
async function writeTo(call, agent) {
    const written = await vscode.window.showInputBox({
        title: `Message to ${shownName(agent)}`,
        prompt: "The agent reads it as a comment from the editor, not as your own words.",
        validateInput: problem,
    });
    if (written === undefined || problem(written))
        return;
    const [went, line] = await delivered(call, agent, written);
    const { showInformationMessage, showWarningMessage } = vscode.window;
    await (went ? showInformationMessage(line) : showWarningMessage(line));
}
async function selectFolder({ worktree }) {
    if (worktree === null)
        return;
    const target = vscode.Uri.file(worktree);
    const listed = vscode.workspace.getWorkspaceFolder(target) !== undefined;
    await (listed ? vscode.commands.executeCommand("revealInExplorer", target) : vscode.window.showInformationMessage(NOT_LISTED));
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
                await writeTo(call, node.subject);
        }),
        vscode.commands.registerCommand("crazyagent.agents.worktree", async (node) => {
            if (node?.subject)
                await selectFolder(node.subject);
        }),
    ];
}
