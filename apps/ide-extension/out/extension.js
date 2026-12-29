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
const context_js_1 = require("./context.js");
const session_js_1 = require("./session.js");
const settings_js_1 = require("./settings.js");
const LOST = "CrazyAgent is not connected to this editor: its one-time key could not be used. Another extension may have taken it. Open the IDE again from CrazyAgent; if this comes back, do not trust the extensions you approved for this project.";
function activate(context) {
    const call = (0, session_js_1.connectHost)(process.env, context.secrets, () => void vscode.window.showErrorMessage(LOST));
    context.subscriptions.push(...(0, settings_js_1.holdSettings)(process.env), ...(0, agents_js_1.agentsView)(call), ...(0, context_js_1.contextView)());
}
