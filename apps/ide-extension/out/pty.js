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
exports.HostPty = void 0;
const node_string_decoder_1 = require("node:string_decoder");
const vscode = __importStar(require("vscode"));
const screen_js_1 = require("./screen.js");
const words_js_1 = require("./words.js");
const INPUT_BYTES_MAX = 16 * 1024;
const SIDE_MAX = 1_000;
const TRIES_MAX = 5;
const AGAIN_MS = 500;
const LOST = "CrazyAgent does not answer, so this terminal is lost.";
const LEAVE = "Press any key to close it.";
const UNENDED = "agents_stop_unconfirmed";
const later = (ms) => new Promise((done) => setTimeout(done, ms));
const side = (cells, usual) => Math.min(SIDE_MAX, Math.max(1, Math.trunc(cells ?? usual)));
class HostPty {
    #call;
    #from;
    #written = new vscode.EventEmitter();
    #closed = new vscode.EventEmitter();
    onDidWrite = this.#written.event;
    onDidClose = this.#closed.event;
    shown;
    #settle = () => undefined;
    #id;
    #over = false;
    #left = false;
    #keys = new screen_js_1.Typed();
    #typed = [];
    #sized;
    #sending = false;
    constructor(call, from) {
        this.#call = call;
        this.#from = from;
        this.shown = new Promise((settle) => (this.#settle = settle));
    }
    open(size) {
        void this.#run(size);
    }
    close() {
        this.#left = true;
        this.#settle(false);
        if (this.#id !== undefined)
            void this.#close(this.#id);
    }
    async #close(terminal) {
        const reply = await this.#call("ide.terminal_close", { terminal }).catch(() => undefined);
        if (reply !== undefined && reply.kind !== "ok" && reply.code === UNENDED)
            await vscode.window.showWarningMessage((0, words_js_1.refusal)(reply.code));
    }
    handleInput(text) {
        if (this.#over)
            return this.#closed.fire();
        this.#typed.push(Buffer.from(this.#keys.sent(text), "utf8"));
        void this.#send();
    }
    setDimensions({ rows, columns }) {
        this.#sized = { rows: side(rows, 24), cols: side(columns, 80) };
        void this.#send();
    }
    async #run(size) {
        const cells = { rows: side(size?.rows, 24), cols: side(size?.columns, 80) };
        try {
            if ("terminal" in this.#from) {
                this.#id = this.#from.terminal;
                this.#sized = size && cells;
            }
            else {
                const reply = await this.#call("ide.terminal_open", { level: this.#from.level, ...cells });
                if (reply.kind !== "ok")
                    return this.#end((0, words_js_1.refusal)(reply.code));
                this.#id = reply.data.terminal;
            }
            if (this.#left)
                return this.close();
            void this.#send();
            await this.#read(this.#id);
        }
        catch {
            this.#end(LOST);
        }
    }
    async #read(terminal) {
        const text = new node_string_decoder_1.StringDecoder("utf8");
        const screen = new screen_js_1.Screen();
        let from = 0;
        while (!this.#left) {
            const reply = await this.#again("ide.terminal_read", { terminal, from });
            if (this.#left)
                return;
            if (reply.kind !== "ok")
                return this.#end((0, words_js_1.refusal)(reply.code));
            this.#settle(true);
            const { data_hex, next, ended } = reply.data;
            from = next;
            const shown = screen.shown(text.write(Buffer.from(data_hex, "hex")));
            if (shown !== "")
                this.#written.fire(shown);
            if (ended)
                return this.#closed.fire();
        }
    }
    async #again(name, args) {
        for (let tries = 1;; tries += 1) {
            try {
                return await this.#call(name, args);
            }
            catch (error) {
                if (tries === TRIES_MAX || this.#left)
                    throw error;
                await later(AGAIN_MS);
            }
        }
    }
    async #send() {
        if (this.#sending || this.#id === undefined)
            return;
        this.#sending = true;
        const terminal = this.#id;
        try {
            while (!this.#over && !this.#left && (this.#sized !== undefined || this.#typed.length > 0)) {
                const size = this.#sized;
                this.#sized = undefined;
                if (size !== undefined)
                    await this.#call("ide.terminal_resize", { terminal, ...size });
                const bytes = Buffer.concat(this.#typed);
                this.#typed = bytes.length > INPUT_BYTES_MAX ? [bytes.subarray(INPUT_BYTES_MAX)] : [];
                if (bytes.length === 0)
                    continue;
                const data_hex = bytes.subarray(0, INPUT_BYTES_MAX).toString("hex");
                const reply = await this.#call("ide.terminal_input", { terminal, data_hex });
                if (reply.kind !== "ok")
                    this.#say(`${(0, words_js_1.refusal)(reply.code)} What you typed was not taken.`);
            }
        }
        catch {
            this.#say("CrazyAgent did not answer. What you typed last may not have been taken.");
        }
        finally {
            this.#sending = false;
        }
    }
    #say(line) {
        this.#written.fire(`\r\n${line}\r\n`);
    }
    #end(line) {
        this.#settle(false);
        if (this.#left || this.#over)
            return;
        this.#over = true;
        this.#say(`${line} ${LEAVE}`);
    }
}
exports.HostPty = HostPty;
