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
exports.activate = activate;
const vscode = __importStar(require("vscode"));
const agents_js_1 = require("./agents.js");
const asked_js_1 = require("./asked.js");
const changes_view_js_1 = require("./changes-view.js");
const comments_js_1 = require("./comments.js");
const context_js_1 = require("./context.js");
const git_relay_js_1 = require("./git-relay.js");
const readonly_js_1 = require("./readonly.js");
const reveal_js_1 = require("./reveal.js");
const scm_js_1 = require("./scm.js");
const session_js_1 = require("./session.js");
const sets_js_1 = require("./sets.js");
const settings_js_1 = require("./settings.js");
const shells_js_1 = require("./shells.js");
const terminal_js_1 = require("./terminal.js");
const unsaved_js_1 = require("./unsaved.js");
const warning_js_1 = require("./warning.js");
const LOST = "This editor is not connected to CrazyAgent, so its side panel cannot work. Press Close editor above it in CrazyAgent, then open it again.";
function changes(call, state) {
    if (!call)
        return (0, changes_view_js_1.changesView)(undefined);
    const sets = (0, sets_js_1.changeSets)(call);
    return [
        sets,
        ...(0, changes_view_js_1.changesView)(sets),
        ...(0, scm_js_1.sourceControl)(call, sets, state),
        ...(0, comments_js_1.changeComments)(call, sets),
        ...(0, warning_js_1.settingsWarning)(sets),
    ];
}
function activate(context) {
    const call = (0, session_js_1.connectHost)(process.env, context.secrets, () => void vscode.window.showErrorMessage(LOST));
    context.subscriptions.push(...(0, settings_js_1.keepSettings)(process.env), ...(0, git_relay_js_1.gitRelay)(call, process.env), ...(0, unsaved_js_1.reportUnsaved)(call), ...(0, agents_js_1.agentsView)(call), ...(0, context_js_1.contextView)(), ...(0, readonly_js_1.editAnywayCommand)(call), ...(0, terminal_js_1.terminals)(call, process.env), ...(0, shells_js_1.endShells)(vscode.window, (pid, signal) => process.kill(pid, signal)), ...changes(call, context.workspaceState), ...(call ? (0, asked_js_1.doAsked)(call, new Map([["reveal", reveal_js_1.reveal], ["terminal", (0, terminal_js_1.showTerminal)(call)]])) : []));
}
