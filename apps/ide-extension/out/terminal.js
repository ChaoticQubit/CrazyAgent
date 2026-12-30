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
exports.terminals = terminals;
exports.showTerminal = showTerminal;
const vscode = __importStar(require("vscode"));
const pty_js_1 = require("./pty.js");
const ACCESS = "CRAZYAGENT_IDE_ACCESS";
const ACCESS_KEY = "crazyagent.ideAccess";
const RAISE = "Raise project access to use this.";
const ID = /^[a-z0-9-]{1,64}$/;
const LEVELS = [
    { level: "sandboxed", name: "Sandboxed", part: "sandboxed" },
    { level: "own_branch", name: "Own branch", part: "ownBranch" },
    { level: "full", name: "Full access", part: "full" },
];
function projectLevel(env) {
    return LEVELS.find(({ level }) => level === env[ACCESS])?.level ?? "sandboxed";
}
function terminals(call, env) {
    if (!call)
        return [];
    void vscode.commands.executeCommand("setContext", ACCESS_KEY, projectLevel(env));
    const { registerCommand } = vscode.commands;
    const raise = () => void vscode.window.showInformationMessage(RAISE);
    const offered = LEVELS.flatMap(({ level, name, part }) => {
        const options = () => ({ name, pty: new pty_js_1.HostPty(call, { level }) });
        return [
            vscode.window.registerTerminalProfileProvider(`crazyagent.${part}`, {
                provideTerminalProfile: () => new vscode.TerminalProfile(options()),
            }),
            registerCommand(`crazyagent.terminal.${part}`, () => vscode.window.createTerminal(options()).show()),
        ];
    });
    return [
        ...offered,
        registerCommand("crazyagent.terminal.ownBranchAbove", raise),
        registerCommand("crazyagent.terminal.fullAbove", raise),
    ];
}
function showTerminal(call) {
    return async ({ terminal }) => {
        if (typeof terminal !== "string" || !ID.test(terminal))
            return false;
        const pty = new pty_js_1.HostPty(call, { terminal });
        vscode.window.createTerminal({ name: "Project command", pty }).show();
        return pty.shown;
    };
}
