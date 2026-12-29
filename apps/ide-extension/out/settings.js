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
exports.keepSettings = keepSettings;
const node_fs_1 = require("node:fs");
const node_util_1 = require("node:util");
const vscode = __importStar(require("vscode"));
const LOCKED_FILE = "CRAZYAGENT_IDE_LOCKED_FILE";
const BYTES_MAX = 64 * 1024;
function namedIn(file) {
    const none = new Map();
    if (file === undefined || file === "")
        return none;
    try {
        if ((0, node_fs_1.statSync)(file).size > BYTES_MAX)
            return none;
        const named = JSON.parse((0, node_fs_1.readFileSync)(file, "utf8"));
        if (named === null || typeof named !== "object" || Array.isArray(named))
            return none;
        return new Map(Object.entries(named));
    }
    catch {
        return none;
    }
}
function restore(key, value) {
    const settings = vscode.workspace.getConfiguration();
    const set = settings.inspect(key);
    const holds = set?.globalValue === undefined ? settings.get(key) : set.globalValue;
    if ((0, node_util_1.isDeepStrictEqual)(holds, value))
        return;
    settings.update(key, value, vscode.ConfigurationTarget.Global).then(undefined, () => undefined);
}
function keepSettings(env) {
    const named = namedIn(env[LOCKED_FILE]);
    named.forEach((value, key) => restore(key, value));
    if (named.size === 0)
        return [];
    return [
        vscode.workspace.onDidChangeConfiguration((change) => {
            named.forEach((value, key) => {
                if (change.affectsConfiguration(key))
                    restore(key, value);
            });
        }),
    ];
}
