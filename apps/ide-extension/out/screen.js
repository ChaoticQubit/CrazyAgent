"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.Typed = exports.Screen = void 0;
const ESC = "\x1b";
const BELL = "\x07";
const PASTE = `${ESC}[200~`;
const PASTE_OVER = `${ESC}[201~`;
const PLAIN = "\x07\b\t\n\v\f\r\x0e\x0f";
const STRINGS = "]PX^_";
const SEQUENCE_MAX = 512;
const KEY = /^(?:[\x00-\x08\x0b\x0c\x0e-\x1a\x1c-\x1f\x7f]|\x1b(?:\[(?:[1-9]\d?(?:;[1-9]\d?)?)?[A-HP-S~]|O[A-HP-S]))$/;
const END = /\x1b\[201~\r?$/;
const MARK = /(?:\x1b\[|\x9b)0*20[01](?:[:;][\d:;]*)?~/g;
const MARK_BEGUN = /(?:\x1b(?:\[[\d:;]*)?|\x9b[\d:;]*)$/;
const MARK_MAX = 32;
const PASTE_IDLE_MS = 1_000;
class Screen {
    #state = "text";
    #bell = false;
    #held = "";
    shown(text) {
        let out = "";
        for (const char of text)
            out += this.#next(char);
        return out;
    }
    #next(char) {
        const code = char.codePointAt(0) ?? 0;
        if (code >= 0x80 && code < 0xa0)
            return this.#next(ESC) + this.#next(String.fromCharCode(code - 0x40));
        if (char === ESC)
            return this.#turn("escape", ESC);
        if (code === 0x18 || code === 0x1a)
            return this.#turn("text");
        if (this.#state === "string")
            return char === BELL && this.#bell ? this.#turn("text") : "";
        if (code < 0x20)
            return PLAIN.includes(char) ? char : "";
        if (code === 0x7f)
            return "";
        if (this.#state === "text")
            return char;
        if (code > 0x7f)
            return this.#turn("text") + char;
        return this.#sequence(char, code);
    }
    #sequence(char, code) {
        const first = this.#held === ESC;
        if (first && char === "[")
            return this.#turn("control", `${ESC}[`);
        if (first && STRINGS.includes(char)) {
            this.#bell = char === "]";
            return this.#turn("string");
        }
        const whole = this.#held + char;
        const control = this.#state === "control";
        if (code < (control ? 0x40 : 0x30)) {
            this.#held = whole.slice(0, SEQUENCE_MAX);
            return "";
        }
        this.#turn("text");
        const refused = whole.length > SEQUENCE_MAX || (control && char === "t") || whole === `${ESC}\\`;
        return refused ? "" : whole;
    }
    #turn(state, held = "") {
        this.#state = state;
        this.#held = held;
        return "";
    }
}
exports.Screen = Screen;
class Typed {
    #now;
    #pasting = false;
    #held = "";
    #heard = 0;
    constructor(now = () => performance.now()) {
        this.#now = now;
    }
    sent(text) {
        const over = this.#pasting && this.#now() - this.#heard >= PASTE_IDLE_MS;
        if (over)
            this.#ended();
        return (over ? PASTE_OVER : "") + this.#taken(text);
    }
    #taken(text) {
        if (this.#pasting)
            return KEY.test(text) ? text : this.#pasted(text);
        const at = text.indexOf(PASTE);
        if (at >= 0)
            return text.slice(0, at) + PASTE + this.#pasted(text.slice(at + PASTE.length));
        return END.test(text) ? PASTE + this.#pasted(text) : text;
    }
    #pasted(text) {
        const whole = this.#held + text;
        const end = END.exec(whole);
        if (end !== null) {
            this.#ended();
            return plain(whole.slice(0, end.index)) + end[0];
        }
        if (!this.#pasting || text.length > 1)
            this.#heard = this.#now();
        this.#pasting = true;
        const begun = MARK_BEGUN.exec(whole)?.[0] ?? "";
        this.#held = begun.length > MARK_MAX ? "" : begun;
        return plain(whole.slice(0, whole.length - this.#held.length));
    }
    #ended() {
        this.#pasting = false;
        this.#held = "";
    }
}
exports.Typed = Typed;
function plain(text) {
    return text.replace(MARK, "").replace(/[^\P{Cc}\t\r\n]/gu, "");
}
